//! Opening the form of a model server and saving it.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::re_exports::{MasterId, ServerAddress};
use client_state::view::{
    ClientEvent, Intent, IntentFailure, IntentReply, IntentStatus, ModelServerView,
};
use iced::Task;

use crate::app::{App, Layer, LayerId, Message};
use crate::form::Validate;

use super::{ServerForm, ServerMsg};

impl App {
    fn model_server_open(
        &mut self,
        owner: LayerId,
        master: MasterId,
        address: &ServerAddress,
    ) -> Task<Message> {
        let listed = self.catalog.offers.get(&master).and_then(|offers| {
            offers
                .servers
                .iter()
                .find(|server| server.address == *address)
        });
        let Some(listed) = listed.cloned() else {
            return Task::none();
        };
        let form = ServerForm::new(master, listed);
        match self
            .layers
            .push_child(owner, Layer::ModelServer(Box::new(form)))
        {
            Some(_) => crate::wizard::focus_first(),
            None => Task::none(),
        }
    }

    pub(crate) fn model_server_update(&mut self, message: ServerMsg) -> Task<Message> {
        if let ServerMsg::Open(owner, master, address) = &message {
            return self.model_server_open(*owner, *master, address);
        }
        let Some(form) = self.layers.model_server_mut().filter(|form| !form.busy()) else {
            return Task::none();
        };
        match message {
            ServerMsg::Requests(typed) => form.values.requests = typed,
            ServerMsg::Order(order) => form.values.order = order,
            ServerMsg::FirstToken(typed) => form.values.first_token = typed,
            ServerMsg::Save => self.model_server_save(),
            ServerMsg::Open(..) => {}
        }
        Task::none()
    }

    fn model_server_save(&mut self) {
        let Some(form) = self.layers.model_server_mut() else {
            return;
        };
        form.checked = !form.values.validate().is_empty();
        let Ok(settings) = form.values.settings() else {
            return;
        };
        let intent = Intent::SetModelServer {
            master: form.master,
            server: ModelServerView {
                address: form.address.clone(),
                settings,
            },
        };
        let saving = self.submit_id(intent);
        if let Some(form) = self.layers.model_server_mut() {
            form.saving = saving;
            form.failure = saving.is_none().then_some(IntentFailure::NotConnected);
        }
    }

    /// Routes the answer of a save; false when it is not the form's.
    pub(crate) fn model_server_event(&mut self, event: &ClientEvent) -> bool {
        let ClientEvent::Intent { id, status, .. } = event else {
            return false;
        };
        let Some(form) = self
            .layers
            .model_server_mut()
            .filter(|form| form.saving == Some(*id))
        else {
            return false;
        };
        let failure = match status {
            IntentStatus::Queued => return true,
            IntentStatus::Completed(IntentReply::ModelServer(_)) => {
                let master = form.master;
                self.layers.set_model_server(None);
                let _asked = self.refresh_offers(master);
                return true;
            }
            IntentStatus::Completed(_) => IntentFailure::MalformedResponse,
            IntentStatus::Failed(failure) => failure.clone(),
            IntentStatus::Conflict(problem) => IntentFailure::Conflict(problem.clone()),
            IntentStatus::Uncertain => IntentFailure::Abandoned,
        };
        form.saving = None;
        form.failure = Some(failure);
        true
    }

    /// No answer comes any more, so the form can be closed again.
    pub(crate) fn model_server_runtime_stopped(&mut self) {
        if let Some(form) = self.layers.model_server_mut()
            && form.saving.take().is_some()
        {
            form.failure = Some(IntentFailure::Abandoned);
        }
    }
}
