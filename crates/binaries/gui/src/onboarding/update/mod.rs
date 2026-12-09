//! Setup events.
use crate::prelude::*;

use client_state::view::{Intent, Mutation};
use iced::Task;

use crate::app::{App, Message};
use crate::connection::{ConnMsg, Request};
use crate::wizard::{Effect, Nav};

use super::facts::{Step, derive};
use super::{OnbMsg, Screen};

impl App {
    /// Applies a setup event.
    pub(crate) fn onboarding_update(&mut self, message: OnbMsg) -> Task<Message> {
        match message {
            OnbMsg::Nav(Nav::Primary) => return self.onboarding_primary(),
            OnbMsg::Nav(Nav::Esc) if self.layers.confirmation().is_some() => {
                self.layers.set_confirmation(None);
            }
            OnbMsg::Nav(nav) => return self.onboarding_cancel(nav),
            OnbMsg::DeviceName(name) => {
                if let Some(draft) = &mut self.onboarding.device {
                    draft.name = Some(name);
                    self.onboarding.flow.touch();
                }
            }
            OnbMsg::OpenChecklist => self.onboarding.checklist = true,
            OnbMsg::CloseChecklist => self.onboarding.checklist = false,
            OnbMsg::Resume => {
                self.onboarding.checklist = false;
                self.onboarding.dismissed = false;
                self.onboarding.active = true;
            }
            OnbMsg::OpenChat => self.onboarding_open_chat(),
            OnbMsg::Retry(master) => {
                let _ = self.refresh_offers(master);
            }
        }
        Task::none()
    }

    fn onboarding_cancel(&mut self, nav: Nav) -> Task<Message> {
        if self.onboarding.checklist {
            self.onboarding.checklist = false;
            return Task::none();
        }
        let can_skip = !self.connection.masters.is_empty();
        match self.onboarding.flow.update(nav, None) {
            Effect::Cancel if can_skip => self.onboarding_skip(),
            Effect::Cancel => {
                self.onboarding.flow.clean();
                if let Some(form) = self.layers.add_draft_mut() {
                    drop(form.uri.take());
                }
            }
            Effect::ConfirmDiscard => self.ask_discard(),
            Effect::Focus(forward) => return crate::wizard::focus_step(forward),
            _ => {}
        }
        Task::none()
    }

    fn onboarding_skip(&mut self) {
        if self.connection.masters.is_empty() {
            return;
        }
        self.onboarding.dismissed = true;
        self.onboarding.checklist = false;
        self.onboarding.device = None;
        self.onboarding.flow.clean();
        if let Some(form) = self.layers.add_draft_mut() {
            drop(form.uri.take());
        }
    }

    fn onboarding_open_chat(&mut self) {
        let master = self.setup_master().map(|m| m.id);
        let session = self
            .model
            .list
            .sessions
            .iter()
            .find(|s| Some(s.id.master()) == master && !s.archived)
            .map(|s| s.id);
        self.onboarding.dismissed = true;
        self.onboarding.active = false;
        self.onboarding.checklist = false;
        if let Some(session) = session {
            self.switch_to(session);
            self.open_active();
        }
    }

    fn onboarding_primary(&mut self) -> Task<Message> {
        if self.onboarding.checklist {
            let step = derive(&self.onboarding_facts()).0;
            self.onboarding.checklist = false;
            self.onboarding.dismissed = step == Step::Done;
            return Task::none();
        }
        let (step, hold) = match self.onboarding_screen() {
            Screen::Step(step, hold) => (step, hold),
            Screen::Done => {
                self.onboarding_open_chat();
                return Task::none();
            }
            _ => return Task::none(),
        };
        if self.onboarding_blocked(step, hold).is_some() {
            self.onboarding.flow.attempt();
            if step != Step::Master {
                return Task::none();
            }
        }
        match step {
            Step::Master => return self.connection_update(ConnMsg::ConnectGo),
            Step::Device => self.device_confirm(),
            Step::Done => {}
            step => {
                let master = self.setup_master().map(|m| m.id);
                if let Some(route) = master.and_then(|m| super::Route::of(step, m)) {
                    return self.open_route(route);
                }
            }
        }
        Task::none()
    }

    /// Saves the confirmed device name, if it changed, and moves on.
    fn device_confirm(&mut self) {
        let Some(draft) = self.onboarding.device.take() else {
            return;
        };
        self.onboarding.flow.clean();
        let name = draft.name.as_deref().map(str::trim).unwrap_or_default();
        let entry = self.connection.entry(draft.master);
        let device = entry.and_then(|m| m.device.as_ref());
        if let Some(device) = device
            && !name.is_empty()
            && name != device.name
        {
            let rename = Mutation::RenameDevice {
                master: draft.master,
                device: device.id,
                name: name.to_owned(),
            };
            self.track(Intent::Mutate(rename), Request::Rename(draft.master));
        }
    }
}
