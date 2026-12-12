//! Qualified device-name form, shared by Masters and Setup.
use crate::prelude::*;

use client_state::re_exports::DeviceId;
use client_state::view::{
    ClientEvent, Intent, IntentFailure, IntentReply, IntentStatus, Mutation, MutationKind, Q,
    ReadRequest, Target,
};
use iced::Task;

use crate::app::{App, Layer, LayerId, Message};
use crate::form::{
    Binding, Draft, Failure, FieldIssue, PhaseFailure, PhaseState, Purpose, Recovery, Submission,
    Validate,
};

pub(crate) use view::view;

mod view;

const MAX_NAME: usize = client_state::view::MAX_INVITE_LABEL;
const FIELD_ID: &str = "rename-device";

#[derive(Clone, Debug)]
pub(crate) enum NameMsg {
    Edit(LayerId, String),
    Save(LayerId),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum NameField {
    Name,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum NameIssue {
    Blank,
    TooLong,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Phase {
    Rename,
}

#[derive(Debug)]
pub(crate) struct DeviceName {
    target: Q<DeviceId>,
    draft: Draft<String>,
    setup: bool,
    attempted: bool,
    submission: Option<Submission<Phase, PhaseFailure>>,
}

impl DeviceName {
    pub(crate) fn new(target: Q<DeviceId>, name: String, setup: bool) -> Self {
        Self {
            target,
            draft: Draft::new(name.clone(), name.trim().to_owned()),
            setup,
            attempted: false,
            submission: None,
        }
    }

    pub(crate) fn dirty(&self) -> bool {
        self.draft.is_dirty_by(|name| name.trim().to_owned())
    }

    fn state(&self) -> Option<&PhaseState<PhaseFailure>> {
        self.submission
            .as_ref()
            .and_then(Submission::current)
            .map(|(_, state)| state)
    }

    pub(crate) fn busy(&self) -> bool {
        matches!(
            self.state(),
            Some(
                PhaseState::Preparing(_)
                    | PhaseState::Waiting { .. }
                    | PhaseState::Uncertain { .. }
            )
        )
    }

    fn binding(&self) -> Option<(Purpose, Binding)> {
        match self.state()? {
            PhaseState::Waiting { purpose, binding }
            | PhaseState::Uncertain { purpose, binding } => Some((*purpose, *binding)),
            _ => None,
        }
    }

    fn verifying(&self) -> bool {
        matches!(self.state(), Some(PhaseState::Failed(Failure::Verify(_))))
    }
}

impl Validate for DeviceName {
    type Field = NameField;
    type Issue = NameIssue;

    fn validate(&self) -> Vec<FieldIssue<NameField, NameIssue>> {
        let name = self.draft.values().trim();
        let issue = if name.is_empty() {
            NameIssue::Blank
        } else if name.len() > MAX_NAME {
            NameIssue::TooLong
        } else {
            return Vec::new();
        };
        vec![FieldIssue {
            field: NameField::Name,
            issue,
        }]
    }
}

impl App {
    pub(crate) fn device_name_update(&mut self, message: NameMsg) -> Task<Message> {
        let owner = match &message {
            NameMsg::Edit(owner, _) | NameMsg::Save(owner) => *owner,
        };
        if self.layers.focus_key() != Some(owner) {
            return Task::none();
        }
        let Some(Layer::DeviceRename(form)) = self.layers.layer_mut(owner) else {
            return Task::none();
        };
        if form.busy() {
            return Task::none();
        }
        if let NameMsg::Edit(_, text) = message {
            if !form.verifying() {
                *form.draft.values_mut() = text;
            }
            return Task::none();
        }
        form.attempted = true;
        if !form.validate().is_empty() {
            return iced::widget::operation::focus(FIELD_ID);
        }
        let (target, setup) = (form.target, form.setup);
        let master = target.master();
        if !form.dirty() && !form.verifying() {
            return self.device_name_complete(owner, master, setup);
        }
        if self
            .connection
            .entry(master)
            .is_none_or(|entry| !entry.ready())
        {
            return Task::none();
        }
        let submission = form
            .submission
            .get_or_insert_with(|| Submission::new(owner, [Phase::Rename]));
        let Some(purpose) = submission.begin(&Phase::Rename) else {
            return Task::none();
        };
        let request = match purpose {
            Purpose::Mutate => Intent::Mutate(Mutation::RenameDevice {
                master,
                device: *target.id(),
                name: form.draft.values().trim().to_owned(),
            }),
            Purpose::Verify => Intent::Read(ReadRequest::ListDevices(master)),
        };
        let sent = self.sink.as_ref().map(|sink| sink.submit(request));
        match sent {
            Some(Ok(id)) => {
                submission.bind(
                    &Phase::Rename,
                    Binding {
                        owner,
                        intent: Q::new(master, id),
                    },
                );
            }
            Some(Err(_)) => {
                submission.dispatch_failed(&Phase::Rename, PhaseFailure::SubmissionUnavailable);
            }
            None => {
                submission.dispatch_failed(&Phase::Rename, PhaseFailure::MissingConnection);
            }
        }
        Task::none()
    }

    pub(crate) fn device_name_event(&mut self, event: &ClientEvent) -> Option<Task<Message>> {
        let ClientEvent::Intent { id, status, action } = event else {
            return None;
        };
        let form = self.layers.device_rename()?;
        let (purpose, binding) = form.binding()?;
        let target = form.target;
        let master = target.master();
        if *binding.intent.id() != *id
            || action.as_ref().is_some_and(|action| {
                purpose != Purpose::Mutate
                    || action.kind != MutationKind::RenameDevice
                    || action.target != Target::Device(target)
            })
        {
            return None;
        }
        let Layer::DeviceRename(form) = self.layers.layer_mut(binding.owner)? else {
            return None;
        };
        let submission = form.submission.as_mut()?;
        match status {
            IntentStatus::Queued => {}
            IntentStatus::Uncertain => {
                submission.mark_uncertain(&Phase::Rename, binding);
            }
            IntentStatus::Failed(failure) => {
                let failure = if matches!(
                    failure,
                    IntentFailure::Abandoned
                        | IntentFailure::UnexpectedResponse { .. }
                        | IntentFailure::MalformedResponse
                ) {
                    Failure::Verify(PhaseFailure::Request(
                        failure.clone(),
                        Recovery::RetryVerification,
                    ))
                } else {
                    Failure::Retry(PhaseFailure::Request(failure.clone(), Recovery::Normal))
                };
                submission.failed(&Phase::Rename, binding, failure);
            }
            IntentStatus::Conflict(problem) => {
                submission.failed(
                    &Phase::Rename,
                    binding,
                    Failure::Retry(PhaseFailure::Request(
                        IntentFailure::Conflict(problem.clone()),
                        Recovery::Normal,
                    )),
                );
            }
            IntentStatus::Completed(reply) => {
                match (purpose, reply) {
                    (Purpose::Mutate, IntentReply::Device(row, _))
                        if row.id == *target.id() && row.name == form.draft.values().trim() => {}
                    (Purpose::Verify, IntentReply::Devices(rows)) => {
                        let found = rows.iter().any(|row| {
                            row.id == *target.id() && row.name == form.draft.values().trim()
                        });
                        if !found {
                            submission.verified_for_retry(&Phase::Rename, binding);
                            return Some(Task::none());
                        }
                    }
                    _ => {
                        submission.failed(
                            &Phase::Rename,
                            binding,
                            Failure::Verify(PhaseFailure::UnexpectedReply),
                        );
                        return Some(Task::none());
                    }
                }
                if submission.committed(&Phase::Rename, binding) {
                    let setup = form.setup;
                    let name = form.draft.values().trim().to_owned();
                    if let Some(detail) = self.connection.detail_of(master)
                        && let Some(devices) = &mut detail.devices
                        && let Some(device) = devices.iter_mut().find(|row| row.id == *target.id())
                    {
                        device.name.clone_from(&name);
                    }
                    if let Some(entry) = self
                        .connection
                        .masters
                        .iter_mut()
                        .find(|entry| entry.id == master)
                        && let Some(device) = &mut entry.device
                        && device.id == *target.id()
                    {
                        device.name.clone_from(&name);
                    }
                    self.connection.feedback(super::Status::DeviceRenamed(name));
                    self.request_lists(master);
                    return Some(self.device_name_complete(binding.owner, master, setup));
                }
            }
        }
        Some(Task::none())
    }

    pub(crate) fn device_name_runtime_stopped(&mut self) {
        if let Some(form) = self.layers.device_rename_mut()
            && let Some((_, binding)) = form.binding()
            && let Some(submission) = form.submission.as_mut()
        {
            submission.failed(
                &Phase::Rename,
                binding,
                Failure::Verify(PhaseFailure::AppStopped),
            );
        }
    }

    fn device_name_complete(
        &mut self,
        owner: LayerId,
        master: client_state::re_exports::MasterId,
        setup: bool,
    ) -> Task<Message> {
        if self.complete_form(owner, None) && setup {
            self.onboarding_device_named(master);
        }
        Task::none()
    }
}
