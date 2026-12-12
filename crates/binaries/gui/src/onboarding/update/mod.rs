//! Setup checklist events and qualified handoffs.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::view::{Intent, Q};
use iced::Task;

use crate::app::{App, Layer, Message};
use crate::connection::{AddForm, ConnectMode, DeviceName};

use super::facts::Status;
use super::{OnbMsg, Step};

impl App {
    pub(crate) fn onboarding_update(&mut self, message: OnbMsg) -> Task<Message> {
        let owner = match message {
            OnbMsg::OpenChecklist => {
                self.layers.set_setup(true);
                return Task::none();
            }
            OnbMsg::CloseChecklist(owner)
            | OnbMsg::Select(owner, _)
            | OnbMsg::Open(owner, _)
            | OnbMsg::Skip(owner, _)
            | OnbMsg::Retry(owner, _) => owner,
        };
        if self.layers.focus_key() != Some(owner) || self.layers.setup_id() != Some(owner) {
            return Task::none();
        }
        let selected = self.setup_master().map(|master| master.id);
        match message {
            OnbMsg::OpenChecklist => {}
            OnbMsg::CloseChecklist(_) => {
                self.onboarding.dismissed = true;
                self.layers.set_setup(false);
            }
            OnbMsg::Select(_, master) => {
                if self.connection.entry(master).is_some() {
                    self.onboarding.selected = Some(master);
                }
            }
            OnbMsg::Open(_, step) if self.onboarding_facts().can_open(step) => {
                self.onboarding
                    .skipped
                    .retain(|entry| *entry != (selected, step));
                return self.open_setup_step(step);
            }
            OnbMsg::Skip(_, step)
                if step != Step::Master && self.onboarding_facts().status(step) == Status::Todo =>
            {
                if !self.onboarding.skipped.contains(&(selected, step)) {
                    self.onboarding.skipped.push((selected, step));
                }
            }
            OnbMsg::Retry(_, step) => {
                if let Some(master) = selected {
                    match self.onboarding_facts().status(step) {
                        Status::Offline => {
                            self.submit(Intent::Connect(master));
                        }
                        Status::Failed if step == Step::Model => {
                            self.refresh_offers(master);
                        }
                        Status::Failed
                            if matches!(step, Step::Project | Step::Session)
                                && self.submit(Intent::Disconnect(master)) =>
                        {
                            self.submit(Intent::Connect(master));
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
        Task::none()
    }

    fn open_setup_step(&mut self, step: Step) -> Task<Message> {
        if step == Step::Master {
            let mode = if self.connection.masters.is_empty() {
                ConnectMode::Local
            } else {
                ConnectMode::Remote
            };
            self.layers.set_connect_form(Some(AddForm::new(mode)));
        } else if let Some(master) = self.setup_master() {
            let id = master.id;
            if step == Step::Device {
                if let Some(device) = &master.device {
                    let form = DeviceName::new(Q::new(id, device.id), device.name.clone(), true);
                    if let Some(owner) = self.layers.setup_id() {
                        self.layers
                            .push_child(owner, Layer::DeviceRename(Box::new(form)));
                    }
                }
            } else {
                return self.open_setup_route(step, id);
            }
        }
        Task::none()
    }
}
