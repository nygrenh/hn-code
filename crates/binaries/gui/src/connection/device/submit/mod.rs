//! Invitation submission bound to the exact mounted device flow.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::view::{Intent, IntentFailure, IntentId, IntentReply, IntentStatus, Mutation, Q};

use crate::app::{App, Layer, LayerId};
use crate::form::{Binding, Failure, PhaseFailure, PhaseState, Purpose, Recovery, Submission};

use super::super::NewInvite;
use super::Phase;

impl App {
    pub(super) fn device_submit(&mut self, owner: LayerId) {
        let Some(Layer::Device(wizard)) = self.layers.layer_mut(owner) else {
            return;
        };
        let draft = wizard.values();
        let Some(master) = draft.master else { return };
        let mutation = Mutation::CreateInvite {
            master,
            label: draft.label.trim().to_owned(),
            ttl_s: draft.ttl_minutes * 60,
        };
        let submission = wizard
            .submission
            .get_or_insert_with(|| Submission::new(owner, [Phase::CreateLink]));
        if submission.begin(&Phase::CreateLink) != Some(Purpose::Mutate) {
            return;
        }
        let sent = self
            .sink
            .as_ref()
            .map(|sink| sink.submit(Intent::Mutate(mutation)));
        match sent {
            Some(Ok(id)) => {
                submission.bind(
                    &Phase::CreateLink,
                    Binding {
                        owner,
                        intent: Q::new(master, id),
                    },
                );
            }
            Some(Err(_)) => {
                submission.dispatch_failed(&Phase::CreateLink, PhaseFailure::SubmissionUnavailable);
            }
            None => {
                submission.dispatch_failed(&Phase::CreateLink, PhaseFailure::MissingConnection);
            }
        }
    }

    pub(in crate::connection) fn device_submission_binding(&self, id: IntentId) -> Option<Binding> {
        match self.layers.device()?.state()? {
            PhaseState::Waiting { binding, .. } | PhaseState::Uncertain { binding, .. }
                if *binding.intent.id() == id =>
            {
                Some(*binding)
            }
            _ => None,
        }
    }

    pub(in crate::connection) fn device_submission_status(
        &mut self,
        binding: Binding,
        status: IntentStatus,
    ) {
        let Some(Layer::Device(wizard)) = self.layers.layer_mut(binding.owner) else {
            return;
        };
        let Some(submission) = &mut wizard.submission else {
            return;
        };
        match status {
            IntentStatus::Queued => {}
            IntentStatus::Uncertain => {
                submission.mark_uncertain(&Phase::CreateLink, binding);
            }
            IntentStatus::Failed(failure) => {
                let uncertain = matches!(
                    failure,
                    IntentFailure::Abandoned
                        | IntentFailure::UnexpectedResponse { .. }
                        | IntentFailure::MalformedResponse
                );
                let cause = PhaseFailure::Request(failure, Recovery::Normal);
                submission.failed(
                    &Phase::CreateLink,
                    binding,
                    if uncertain {
                        Failure::Verify(cause)
                    } else {
                        Failure::Retry(cause)
                    },
                );
            }
            IntentStatus::Conflict(problem) => {
                submission.failed(
                    &Phase::CreateLink,
                    binding,
                    Failure::Retry(PhaseFailure::Request(
                        IntentFailure::Conflict(problem),
                        Recovery::Normal,
                    )),
                );
            }
            IntentStatus::Completed(IntentReply::InviteCreated(created))
                if created.master == binding.intent.master() =>
            {
                self.device_created(binding, (*created).into());
            }
            IntentStatus::Completed(IntentReply::InviteCreated(_)) => {}
            IntentStatus::Completed(_) => {
                submission.failed(
                    &Phase::CreateLink,
                    binding,
                    Failure::Verify(PhaseFailure::UnexpectedReply),
                );
            }
        }
    }

    pub(in crate::connection) fn device_created(&mut self, binding: Binding, invite: NewInvite) {
        let Some(Layer::Device(wizard)) = self.layers.layer_mut(binding.owner) else {
            return;
        };
        if let Some(submission) = &mut wizard.submission
            && submission.committed(&Phase::CreateLink, binding)
        {
            wizard.invite = Some(invite);
            wizard.revealed = false;
            self.connection.feedback(super::super::Status::LinkCreated);
            self.refresh_invites(binding.intent.master());
        }
    }

    pub(crate) fn device_runtime_stopped(&mut self) {
        if let Some(wizard) = self.layers.device_mut()
            && let Some(PhaseState::Waiting { binding, .. } | PhaseState::Uncertain { binding, .. }) =
                wizard.state()
        {
            let binding = *binding;
            if let Some(submission) = &mut wizard.submission {
                submission.failed(
                    &Phase::CreateLink,
                    binding,
                    Failure::Verify(PhaseFailure::AppStopped),
                );
            }
        }
    }
}
