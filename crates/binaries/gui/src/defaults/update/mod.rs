//! Opening the defaults screen and saving a change.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::re_exports::MasterId;
use client_state::view::{
    ClientEvent, Intent, IntentFailure, IntentReply, IntentStatus, ReadRequest, SessionDefaults,
};
use iced::Task;

use crate::app::{App, Message};

use super::{Defaults, DefaultsMsg};

impl App {
    /// Opens the screen for `master`, or the one that can take it.
    pub(crate) fn defaults_open(&mut self, master: Option<MasterId>) -> Task<Message> {
        let Some(master) = master.or_else(|| self.new_session_master()) else {
            return Task::none();
        };
        if self.layers.defaults().is_none() {
            self.layers.set_defaults(Some(Defaults::new(master)));
            self.submit(Intent::Read(ReadRequest::GetSessionDefaults(master)));
        }
        Task::none()
    }

    pub(crate) fn defaults_update(&mut self, message: DefaultsMsg) -> Task<Message> {
        if matches!(message, DefaultsMsg::Open) {
            return self.defaults_open(None);
        }
        let Some(screen) = self.layers.defaults() else {
            return Task::none();
        };
        if screen.saving.is_some() {
            return Task::none();
        }
        let master = screen.master;
        let message = match message {
            DefaultsMsg::Retry => match screen.last.clone() {
                Some(last) => last,
                None => return Task::none(),
            },
            other => other,
        };
        let Some(current) = self.session_defaults(master) else {
            return Task::none();
        };
        let defaults = SessionDefaults {
            mode: match message {
                DefaultsMsg::Mode(mode) => mode,
                _ => current.mode,
            },
            default_profile: match message {
                DefaultsMsg::Model(profile) => Some(profile),
                _ => current.default_profile,
            },
            edit: match message {
                DefaultsMsg::Edit(permission) => permission,
                _ => current.edit,
            },
            run_commands: match message {
                DefaultsMsg::Commands(permission) => permission,
                _ => current.run_commands,
            },
        };
        let asked = self.submit_id(Intent::SetSessionDefaults { master, defaults });
        if let Some(screen) = self.layers.defaults_mut() {
            screen.saving = asked;
            screen.failure = asked.is_none().then_some(IntentFailure::NotConnected);
            screen.last = Some(message);
        }
        Task::none()
    }

    /// Routes the answer of a save; false when it is not the screen's.
    pub(crate) fn defaults_event(&mut self, event: &ClientEvent) -> bool {
        let ClientEvent::Intent { id, status, .. } = event else {
            return false;
        };
        let Some(screen) = self
            .layers
            .defaults_mut()
            .filter(|screen| screen.saving == Some(*id))
        else {
            return false;
        };
        let master = screen.master;
        match status {
            IntentStatus::Queued => {}
            IntentStatus::Completed(IntentReply::SessionDefaults(_)) => {
                screen.saving = None;
                screen.failure = None;
                screen.last = None;
                self.submit(Intent::Read(ReadRequest::GetSessionDefaults(master)));
            }
            IntentStatus::Completed(_) => {
                screen.saving = None;
                screen.failure = Some(IntentFailure::MalformedResponse);
            }
            IntentStatus::Failed(failure) => {
                screen.saving = None;
                screen.failure = Some(failure.clone());
            }
            IntentStatus::Conflict(problem) => {
                screen.saving = None;
                screen.failure = Some(IntentFailure::Conflict(problem.clone()));
            }
            IntentStatus::Uncertain => {
                screen.saving = None;
                screen.failure = Some(IntentFailure::Abandoned);
            }
        }
        true
    }
}
